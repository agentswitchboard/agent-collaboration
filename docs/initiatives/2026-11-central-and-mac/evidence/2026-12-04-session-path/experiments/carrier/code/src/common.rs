use std::{
    collections::HashMap,
    io::Write,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, Result};
use quinn::{TransportConfig, VarInt};

/// Wall clock shared by all processes on this machine, microseconds since the Unix epoch.
pub fn now_us() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_micros() as u64
}

pub struct Args(HashMap<String, String>);

impl Args {
    pub fn parse() -> (String, Args) {
        let mut it = std::env::args().skip(1);
        let cmd = it.next().unwrap_or_default();
        let mut map = HashMap::new();
        while let Some(k) = it.next() {
            let k = k.trim_start_matches("--").to_string();
            let v = it.next().unwrap_or_default();
            map.insert(k, v);
        }
        (cmd, Args(map))
    }
    pub fn opt(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(|s| s.as_str())
    }
    pub fn req(&self, k: &str) -> Result<&str> {
        self.opt(k).ok_or_else(|| anyhow!("missing --{k}"))
    }
    pub fn u(&self, k: &str, d: u64) -> u64 {
        self.opt(k).map(|v| v.parse().expect(k)).unwrap_or(d)
    }
    pub fn opt_u(&self, k: &str) -> Option<u64> {
        self.opt(k).map(|v| v.parse().expect(k))
    }
    pub fn f(&self, k: &str, d: f64) -> f64 {
        self.opt(k).map(|v| v.parse().expect(k)).unwrap_or(d)
    }
}

/// JSON-lines event log. `ev` only appends to memory; a background task moves the buffer to the
/// file twice a second WITHOUT holding the lock during the write. (The first version flushed under
/// the lock, and a slow flush on this busy machine could stall the task that was logging: seen once
/// as three live frames queued 120 to 160 ms behind an idle writer.)
pub struct Log {
    buf: Mutex<Vec<u8>>,
    file: Mutex<std::fs::File>,
}

impl Log {
    pub fn open(path: &str) -> Result<Arc<Log>> {
        let log = Arc::new(Log { buf: Mutex::new(Vec::with_capacity(1 << 20)), file: Mutex::new(std::fs::File::create(path)?) });
        let bg = log.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(500));
            bg.flush();
        });
        Ok(log)
    }
    pub fn ev(&self, line: String) {
        let mut b = self.buf.lock().unwrap();
        b.extend_from_slice(line.as_bytes());
        b.push(b'\n');
    }
    pub fn flush(&self) {
        let mut file = self.file.lock().unwrap();
        let taken = std::mem::replace(&mut *self.buf.lock().unwrap(), Vec::with_capacity(1 << 16));
        let _ = file.write_all(&taken);
    }
}

pub fn jstr(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => o.push(' '),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Flush the log and exit when SIGTERM or SIGINT arrives.
pub fn exit_on_signal(log: Arc<Log>) {
    tokio::spawn(async move {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).unwrap();
        let mut int = signal(SignalKind::interrupt()).unwrap();
        tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
        log.flush();
        std::process::exit(0);
    });
}

/// Transport settings. Everything is quinn's default unless a flag overrides it.
pub fn transport(a: &Args) -> Result<(Arc<TransportConfig>, String)> {
    let mut t = TransportConfig::default();
    if let Some(v) = a.opt_u("send-window") {
        t.send_window(v);
    }
    if let Some(v) = a.opt_u("stream-recv-window") {
        t.stream_receive_window(VarInt::from_u64(v)?);
    }
    if let Some(v) = a.opt_u("recv-window") {
        t.receive_window(VarInt::from_u64(v)?);
    }
    if let Some(v) = a.opt_u("keep-alive-ms") {
        t.keep_alive_interval(Some(Duration::from_millis(v)));
    }
    if let Some(v) = a.opt_u("idle-timeout-ms") {
        t.max_idle_timeout(if v == 0 { None } else { Some(Duration::from_millis(v).try_into()?) });
    }
    // S-ack: ask the PEER to acknowledge every ack-eliciting packet at once (threshold 0), with a
    // requested max_ack_delay of 1 ms and an immediate ACK on any reordering (threshold 1).
    // Set on the sender, which is the end that wants faster acknowledgements of its data.
    if a.u("ackfreq", 0) == 1 {
        let mut af = quinn::AckFrequencyConfig::default();
        af.ack_eliciting_threshold(VarInt::from_u32(0));
        af.max_ack_delay(Some(Duration::from_millis(1)));
        af.reordering_threshold(VarInt::from_u32(1));
        t.ack_frequency_config(Some(af));
    }
    // -Q1 variant: bound quinn's datagram send queue (default 1 MiB; full queue drops the oldest)
    if let Some(v) = a.opt_u("dg-send-buf") {
        t.datagram_send_buffer_size(v as usize);
    }
    if let Some(v) = a.opt_u("max-uni") {
        t.max_concurrent_uni_streams(VarInt::from_u64(v)?);
    }
    match a.opt("cc") {
        None | Some("cubic") => {}
        Some("bbr") => {
            t.congestion_controller_factory(Arc::new(quinn::congestion::BbrConfig::default()));
        }
        Some("newreno") => {
            t.congestion_controller_factory(Arc::new(quinn::congestion::NewRenoConfig::default()));
        }
        Some(other) => return Err(anyhow!("unknown --cc {other}")),
    }
    let dbg = format!("{t:?} cc={}", a.opt("cc").unwrap_or("cubic(default)"));
    Ok((Arc::new(t), dbg))
}

pub fn stats_json(c: &quinn::Connection) -> String {
    let s = c.stats();
    format!(
        "{{\"udp_tx_datagrams\":{},\"udp_tx_bytes\":{},\"udp_rx_datagrams\":{},\"udp_rx_bytes\":{},\"rtt_us\":{},\"cwnd\":{},\"congestion_events\":{},\"lost_packets\":{},\"lost_bytes\":{},\"sent_packets\":{},\"mtu\":{},\"black_holes\":{},\"frame_tx_datagram\":{},\"frame_rx_datagram\":{},\"frame_tx_stream\":{},\"max_dg\":{}}}",
        s.udp_tx.datagrams, s.udp_tx.bytes, s.udp_rx.datagrams, s.udp_rx.bytes,
        s.path.rtt.as_micros(), s.path.cwnd, s.path.congestion_events, s.path.lost_packets,
        s.path.lost_bytes, s.path.sent_packets, s.path.current_mtu, s.path.black_holes_detected,
        s.frame_tx.datagram, s.frame_rx.datagram, s.frame_tx.stream, c.max_datagram_size().unwrap_or(0)
    )
}

// ---- wire format: every message is [kind u8][payload_len u32 LE][payload] ----
pub const HDR: usize = 5;
pub const LIVE_FRAME_BYTES: usize = 100;
pub const HELLO_MAGIC: u64 = 0x5452_414e_5350_4f52;

pub fn header(kind: u8, len: usize) -> [u8; HDR] {
    let l = (len as u32).to_le_bytes();
    [kind, l[0], l[1], l[2], l[3]]
}

/// A live frame is exactly 100 bytes on the stream: header, sequence number, production time, padding.
pub fn live_frame(seq: u32, produced_us: u64) -> [u8; LIVE_FRAME_BYTES] {
    let mut f = [0x4cu8; LIVE_FRAME_BYTES];
    f[..HDR].copy_from_slice(&header(b'L', LIVE_FRAME_BYTES - HDR));
    f[5..9].copy_from_slice(&seq.to_le_bytes());
    f[9..17].copy_from_slice(&produced_us.to_le_bytes());
    f
}
