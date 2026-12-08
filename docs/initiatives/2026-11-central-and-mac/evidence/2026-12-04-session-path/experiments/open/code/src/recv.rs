//! Receiver: stands in for the reader. QUIC client endpoint; connects through the relay.
use std::{net::SocketAddr, sync::Arc, time::Duration};

use anyhow::{bail, Result};
use quinn::{ClientConfig, Connection, Endpoint, ReadExactError, RecvStream, SendStream};
use rustls::pki_types::CertificateDer;
use tokio::time::Instant;

use crate::common::*;

fn hello(resume_from: u64) -> [u8; 16] {
    let mut h = [0u8; 16];
    h[..8].copy_from_slice(&HELLO_MAGIC.to_le_bytes());
    h[8..].copy_from_slice(&resume_from.to_le_bytes());
    h
}

/// A fresh client config has an empty TLS session cache and an empty address-token store, so the
/// first connection made with it is always a full handshake.
fn client_config(cert: &[u8], a: &Args) -> Result<(ClientConfig, String)> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(cert.to_vec()))?;
    let mut cc = ClientConfig::with_root_certificates(Arc::new(roots))?;
    let (tc, dbg) = transport(a)?;
    cc.transport_config(tc);
    Ok((cc, dbg))
}

fn client_endpoint(cc: ClientConfig) -> Result<Endpoint> {
    let mut ep = Endpoint::client("127.0.0.1:0".parse()?)?;
    ep.set_default_client_config(cc);
    Ok(ep)
}

pub async fn run(a: Args) -> Result<()> {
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
    // give the relay and sender sockets a moment to be bound
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (cc, tc_dbg) = client_config(&cert, &a)?;
    log.ev(format!("{{\"k\":\"start\",\"t\":{},\"mode\":{},\"transport\":{}}}", now_us(), jstr(&mode), jstr(&tc_dbg)));

    let r = match mode.as_str() {
        "resume" => run_resume(&a, &cert, addr, &log).await,
        "idle" => run_idle(&a, cc, addr, &log).await,
        _ => run_streams(cc, addr, &log).await,
    };
    if let Err(e) = &r {
        log.ev(format!("{{\"k\":\"fatal\",\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
    }
    log.ev(format!("{{\"k\":\"end\",\"t\":{}}}", now_us()));
    log.flush();
    Ok(())
}

/// Generic scenario: connect, say hello, read every stream the sender opens until it ends.
async fn run_streams(cc: ClientConfig, addr: SocketAddr, log: &Arc<Log>) -> Result<()> {
    let ep = client_endpoint(cc)?;
    let t0 = now_us();
    let conn = ep.connect(addr, "localhost")?.await?;
    log.ev(format!("{{\"k\":\"connected\",\"t\":{},\"handshake_us\":{}}}", now_us(), now_us() - t0));
    let (mut ctl_tx, mut ctl_rx) = conn.open_bi().await?;
    ctl_tx.write_all(&hello(0)).await?;
    let mut n = [0u8; 1];
    ctl_rx.read_exact(&mut n).await?;
    let ctl_tx = Arc::new(tokio::sync::Mutex::new(ctl_tx));
    let mut tasks = Vec::new();
    for sid in 0..n[0] {
        match conn.accept_uni().await {
            Ok(s) => {
                let (log2, ctl2) = (log.clone(), ctl_tx.clone());
                tasks.push(tokio::spawn(async move {
                    if let Err(e) = read_stream(s, sid, &log2, ctl2).await {
                        log2.ev(format!("{{\"k\":\"stream_err\",\"sid\":{sid},\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
                    }
                }));
            }
            Err(e) => {
                log.ev(format!("{{\"k\":\"accept_err\",\"t\":{},\"e\":{}}}", now_us(), jstr(&e.to_string())));
                break;
            }
        }
    }
    for t in tasks {
        let _ = t.await;
    }
    log.ev(format!("{{\"k\":\"done\",\"t\":{},\"close_reason\":{},\"stats\":{}}}", now_us(), jstr(&format!("{:?}", conn.close_reason())), stats_json(&conn)));
    conn.close(0u32.into(), b"done");
    ep.wait_idle().await;
    Ok(())
}

async fn read_stream(mut s: RecvStream, sid: u8, log: &Arc<Log>, ctl_tx: Arc<tokio::sync::Mutex<SendStream>>) -> Result<()> {
    let mut hdr = [0u8; HDR];
    let mut buf = vec![0u8; 128 * 1024];
    let mut hist_bytes = 0u64;
    let mut next_mark = 0u64;
    loop {
        match s.read_exact(&mut hdr).await {
            Ok(()) => {}
            Err(ReadExactError::FinishedEarly(0)) => break,
            Err(e) => return Err(e.into()),
        }
        let kind = hdr[0];
        let len = u32::from_le_bytes(hdr[1..5].try_into().unwrap()) as usize;
        if len > buf.len() {
            bail!("frame too large: {len}");
        }
        s.read_exact(&mut buf[..len]).await?;
        let t = now_us();
        match kind {
            b'L' => {
                let seq = u32::from_le_bytes(buf[..4].try_into().unwrap());
                let p = u64::from_le_bytes(buf[4..12].try_into().unwrap());
                log.ev(format!("{{\"k\":\"l\",\"sid\":{sid},\"seq\":{seq},\"p\":{p},\"r\":{t}}}"));
            }
            b'H' => {
                hist_bytes += len as u64;
                if hist_bytes >= next_mark {
                    log.ev(format!("{{\"k\":\"h\",\"sid\":{sid},\"bytes\":{hist_bytes},\"r\":{t}}}"));
                    next_mark += 1 << 20;
                }
            }
            b'E' => {
                let start = u64::from_le_bytes(buf[..8].try_into().unwrap());
                let total = u64::from_le_bytes(buf[8..16].try_into().unwrap());
                log.ev(format!("{{\"k\":\"hist_done\",\"sid\":{sid},\"start\":{start},\"total\":{total},\"got\":{hist_bytes},\"r\":{t}}}"));
                ctl_tx.lock().await.write_all(b"h").await?;
            }
            b'S' | b'D' => {
                let idx = u32::from_le_bytes(buf[..4].try_into().unwrap());
                let p = u64::from_le_bytes(buf[4..12].try_into().unwrap());
                log.ev(format!("{{\"k\":\"s\",\"kind\":\"{}\",\"idx\":{idx},\"p\":{p},\"r\":{t},\"n\":{}}}", kind as char, len - 12));
            }
            other => bail!("unknown frame kind {other}"),
        }
    }
    log.ev(format!("{{\"k\":\"stream_end\",\"sid\":{sid},\"t\":{}}}", now_us()));
    Ok(())
}

/// Idle scenario: after the hello nothing is sent by the application. Report when and why the
/// connection ends, or that it is still open after --idle-wait-ms.
async fn run_idle(a: &Args, cc: ClientConfig, addr: SocketAddr, log: &Arc<Log>) -> Result<()> {
    let ep = client_endpoint(cc)?;
    let conn = ep.connect(addr, "localhost")?.await?;
    let (mut ctl_tx, mut ctl_rx) = conn.open_bi().await?;
    ctl_tx.write_all(&hello(0)).await?;
    let mut n = [0u8; 1];
    ctl_rx.read_exact(&mut n).await?;
    let t0 = now_us();
    log.ev(format!("{{\"k\":\"idle_start\",\"t\":{t0}}}"));
    let wait = Duration::from_millis(a.u("idle-wait-ms", 45_000));
    match tokio::time::timeout(wait, conn.closed()).await {
        Ok(reason) => log.ev(format!("{{\"k\":\"idle_closed\",\"t\":{},\"after_us\":{},\"reason\":{}}}", now_us(), now_us() - t0, jstr(&format!("{reason:?}")))),
        Err(_) => log.ev(format!("{{\"k\":\"idle_still_open\",\"t\":{},\"after_us\":{},\"stats\":{}}}", now_us(), now_us() - t0, stats_json(&conn))),
    }
    conn.close(0u32.into(), b"done");
    ep.wait_idle().await;
    Ok(())
}

struct Live {
    conn: Connection,
    stream: RecvStream,
    _ctl: (SendStream, RecvStream),
    last_seq: u32,
}

async fn read_live_frame(s: &mut RecvStream) -> Result<(u32, u64)> {
    let mut f = [0u8; LIVE_FRAME_BYTES];
    s.read_exact(&mut f).await?;
    Ok((u32::from_le_bytes(f[5..9].try_into().unwrap()), u64::from_le_bytes(f[9..17].try_into().unwrap())))
}

/// Connect, ask to continue from `resume_from`, and time how long until the first frame is held.
async fn connect_and_first_frame(ep: &Endpoint, fresh: Option<ClientConfig>, addr: SocketAddr, resume_from: u64, try_0rtt: bool, tag: &str, rep: u64, log: &Arc<Log>) -> Result<Live> {
    let t0 = Instant::now();
    let connecting = match fresh {
        Some(cc) => ep.connect_with(cc, addr, "localhost")?,
        None => ep.connect(addr, "localhost")?,
    };
    let mut zero_rtt = None;
    let mut used_0rtt = false;
    let conn = if try_0rtt {
        match connecting.into_0rtt() {
            Ok((c, accepted)) => {
                zero_rtt = Some(accepted);
                used_0rtt = true;
                c
            }
            Err(connecting) => connecting.await?,
        }
    } else {
        connecting.await?
    };
    let conn_us = t0.elapsed().as_micros();
    let (mut ctl_tx, mut ctl_rx) = conn.open_bi().await?;
    ctl_tx.write_all(&hello(resume_from)).await?;
    let mut n = [0u8; 1];
    ctl_rx.read_exact(&mut n).await?;
    let mut stream = conn.accept_uni().await?;
    let (seq, _) = read_live_frame(&mut stream).await?;
    let first_us = t0.elapsed().as_micros();
    let (accepted, hs_us) = match zero_rtt {
        Some(z) => {
            let acc = z.await;
            (format!("{acc}"), t0.elapsed().as_micros())
        }
        None => ("null".to_string(), conn_us),
    };
    log.ev(format!(
        "{{\"k\":\"reconnect\",\"variant\":{},\"rep\":{rep},\"t\":{},\"resume_from\":{resume_from},\"first_seq\":{seq},\"connect_returned_us\":{conn_us},\"first_frame_us\":{first_us},\"tried_0rtt\":{try_0rtt},\"sent_0rtt\":{used_0rtt},\"zero_rtt_accepted\":{accepted},\"handshake_done_by_us\":{hs_us},\"rtt_us\":{}}}",
        jstr(tag), now_us(), conn.rtt().as_micros()
    ));
    Ok(Live { conn, stream, _ctl: (ctl_tx, ctl_rx), last_seq: seq })
}

/// Reconnect scenario. One full-handshake connection first; then `reps` times: read frames for a
/// while, close, make a new connection and ask to continue from the next frame number.
async fn run_resume(a: &Args, cert: &[u8], addr: SocketAddr, log: &Arc<Log>) -> Result<()> {
    let variant = a.req("resume-variant")?.to_string();
    let reps = a.u("reps", 5);
    let dwell = Duration::from_millis(a.u("dwell-ms", 1500));
    let ep = client_endpoint(client_config(cert, a)?.0)?;
    let mut live = connect_and_first_frame(&ep, None, addr, 0, false, "initial", 0, log).await?;
    for rep in 0..reps {
        let until = Instant::now() + dwell;
        while let Ok(f) = tokio::time::timeout_at(until, read_live_frame(&mut live.stream)).await {
            live.last_seq = f?.0;
        }
        // "full": same UDP socket, but a brand-new client config for this one connection, so there
        // is no TLS session ticket and no address token to use. (A first version used a new
        // endpoint, i.e. a new source port, and the relay, which sends replies to the most recent
        // client address, could misdeliver the server's first flight when the old endpoint's
        // close packet arrived after the new endpoint's first packet.)
        let fresh = match variant.as_str() {
            "full" => Some(client_config(cert, a)?.0),
            "0rtt" => None,
            other => bail!("unknown resume variant {other}"),
        };
        // Ask to continue from the last frame already held (the sender replays it at once). Asking
        // for last+1 at RTT 0 measured the wait for the next 20 ms production tick instead of the
        // reconnect, because the reader was fully caught up.
        let resume_from = live.last_seq as u64;
        live.conn.close(0u32.into(), b"switch");
        live = connect_and_first_frame(&ep, fresh, addr, resume_from, variant == "0rtt", &variant, rep, log).await?;
    }
    live.conn.close(0u32.into(), b"done");
    ep.wait_idle().await;
    Ok(())
}
