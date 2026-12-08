//! Userland UDP relay between receiver (client side) and sender (upstream).
//! Per direction, in this order: blackout drop, seeded random loss, rate cap with a bounded
//! tail-drop queue (strict serialisation at `rate` bytes/s of UDP payload), fixed one-way delay.
//! Carrier-experiment additions (4 Dec): an exact FIFO byte queue (deque of departures) so a time-varying
//! rate schedule ("deep") can be served; queue depth sampled every 10 ms; extra one-way delay on the
//! receiver->sender direction only (--rev-extra-ms); and a UDP control port that drops the next
//! sender->receiver packet of at least N bytes (logical-frame loss injection, --ctl-listen).
use std::{
    net::SocketAddr,
    sync::{mpsc, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use anyhow::Result;

use crate::common::{jstr, now_us, Args};

#[derive(Default)]
struct DirStats {
    pkts_in: u64,
    bytes_in: u64,
    drop_loss: u64,
    drop_queue: u64,
    drop_blackout: u64,
    drop_tail: u64,
    burst_runs: u64,
    burst_cut: u64,
    pkts_out: u64,
    bytes_out: u64,
    send_errors: u64,
    drop_ctl: u64,
    ctl_drops: Vec<(u64, usize)>,
    q_peak: u64,
    x_pkts: u64,
    x_dropped: u64,
    /// queued bytes every 10 ms from the first packet
    q10: Vec<u64>,
    overshoot_us: Vec<u32>,
    per_sec_pkts: Vec<u32>,
    per_sec_bytes: Vec<u64>,
}

struct Blackout {
    first: OnceLock<(Instant, u64)>,
    first_file: Option<String>,
    at: Option<Duration>,
    len: Duration,
    /// Outage started by another process: wall-clock start (us) written into a file, polled every 1 ms (0 = not yet).
    trig_us: std::sync::atomic::AtomicU64,
}

impl Blackout {
    fn active(&self, now: Instant) -> bool {
        let mut inited = false;
        let (first, first_us) = *self.first.get_or_init(|| {
            inited = true;
            (now, now_us())
        });
        if inited {
            if let Some(p) = &self.first_file {
                let _ = std::fs::write(format!("{p}.tmp"), format!("{first_us}"));
                let _ = std::fs::rename(format!("{p}.tmp"), p);
            }
        }
        let tr = self.trig_us.load(std::sync::atomic::Ordering::SeqCst);
        if tr > 0 {
            let w = now_us();
            return w >= tr && w < tr + self.len.as_micros() as u64;
        }
        match self.at {
            Some(at) => now >= first + at && now < first + at + self.len,
            None => false,
        }
    }
}

struct Shaper {
    delay: Duration,
    loss: f64,
    /// Bursty loss: probability that a packet starts a run of 3 to 5 dropped packets (0 = off).
    burst_start: f64,
    burst_left: u32,
    burst_min: u32,
    burst_max: u32,
    /// Per-packet extra one-way delay, uniform in [-jitter, +jitter]. Packets leave in arrival order
    /// (one writer thread waits for each in turn), so jitter never reorders.
    jitter: f64,
    /// Tail drop (data direction only): drop every packet whose wall-clock arrival, modulo the
    /// cycle, falls in [from, to) ms. Used to force the loss of the last piece before a silence.
    tail: Option<(u64, u64, u64)>,
    /// If set, a loss run ends when no packet arrived for this long (a fade is a span of time, not
    /// a count of packets that may be seconds apart). A blackout also ends any loss run.
    burst_gap: Option<Duration>,
    last_in: Option<Instant>,
    rate: f64,
    /// "deep": 2,560 KiB/s, linear to 256 KiB/s over 7.0..7.5 s, held to 18.0 s, back up over 0.5 s.
    sched: Option<String>,
    queue_bytes: f64,
    /// packets accepted and not yet serialised: (time their last byte is served, len)
    q: Arc<Mutex<(std::collections::VecDeque<(Instant, usize)>, u64)>>,
    extra: Duration,
    drop_next: Option<Arc<Mutex<Option<(usize, Instant)>>>>,
    rng: u64,
    free_at: Instant,
    blackout: Arc<Blackout>,
    stats: Arc<Mutex<DirStats>>,
}

fn sched_rate(name: &str, base: f64, secs: f64) -> f64 {
    match name {
        "deep" => {
            let (hi, lo) = (2560.0 * 1024.0, 256.0 * 1024.0);
            if secs < 7.0 {
                hi
            } else if secs < 7.5 {
                hi + (lo - hi) * (secs - 7.0) / 0.5
            } else if secs < 18.0 {
                lo
            } else if secs < 18.5 {
                lo + (hi - lo) * (secs - 18.0) / 0.5
            } else {
                hi
            }
        }
        _ => base,
    }
}

impl Shaper {
    fn rate_at(&self, first: Instant, t: Instant) -> f64 {
        match &self.sched {
            Some(n) => sched_rate(n, self.rate, t.saturating_duration_since(first).as_secs_f64()),
            None => self.rate,
        }
    }
    /// Time at which `len` bytes starting service at `from` finish, integrating the rate schedule in 0.1 ms steps.
    fn advance(&self, first: Instant, from: Instant, len: usize) -> Instant {
        if self.sched.is_none() {
            return from + Duration::from_secs_f64(len as f64 / self.rate);
        }
        let mut t = from;
        let mut left = len as f64;
        let step = Duration::from_micros(100);
        loop {
            let r = self.rate_at(first, t);
            let can = r * step.as_secs_f64();
            if can >= left {
                return t + Duration::from_secs_f64(left / r);
            }
            left -= can;
            t += step;
        }
    }
    fn rand01(&mut self) -> f64 {
        // splitmix64
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Returns the time the packet should leave the relay, or None if it is dropped.
    fn ingress(&mut self, now: Instant, len: usize) -> Option<Instant> {
        let blackout = self.blackout.active(now);
        let (first, _) = *self.blackout.first.get().unwrap();
        let roll = self.rand01();
        let r2 = self.rand01();
        let r3 = self.rand01();
        let r4 = self.rand01();
        let mut st = self.stats.lock().unwrap();
        st.pkts_in += 1;
        st.bytes_in += len as u64;
        {
            let sec = (now - first).as_secs() as usize;
            if st.per_sec_bytes.len() <= sec {
                st.per_sec_bytes.resize(sec + 1, 0);
            }
            st.per_sec_bytes[sec] += len as u64;
        }
        if let (Some(g), Some(last)) = (self.burst_gap, self.last_in) {
            if now.saturating_duration_since(last) > g && self.burst_left > 0 {
                self.burst_left = 0;
                st.burst_cut += 1;
            }
        }
        self.last_in = Some(now);
        if blackout {
            if self.burst_gap.is_some() {
                self.burst_left = 0;
            }
            st.drop_blackout += 1;
            return None;
        }
        if roll < self.loss {
            st.drop_loss += 1;
            return None;
        }
        if self.burst_left > 0 {
            self.burst_left -= 1;
            st.drop_loss += 1;
            return None;
        }
        if self.burst_start > 0.0 {
            if r2 < self.burst_start {
                // this packet plus the rest of a run of burst_min..=burst_max packets
                let span = (self.burst_max - self.burst_min + 1) as f64;
                self.burst_left = self.burst_min - 1 + (r3 * span) as u32;
                st.drop_loss += 1;
                st.burst_runs += 1;
                return None;
            }
        }
        if let Some((cycle, from, to)) = self.tail {
            let m = (now_us() / 1000) % cycle;
            if m >= from && m < to {
                st.drop_tail += 1;
                return None;
            }
        }
        if let Some(dn) = &self.drop_next {
            let mut g = dn.lock().unwrap();
            if let Some((min, until)) = *g {
                if now > until {
                    *g = None;
                } else if len >= min {
                    *g = None;
                    st.drop_ctl += 1;
                    st.ctl_drops.push((now_us(), len));
                    return None;
                }
            }
        }
        let mut depart = now;
        if self.rate > 0.0 {
            let mut q = self.q.lock().unwrap();
            while q.0.front().map(|x| x.0 <= now).unwrap_or(false) {
                let (_, l) = q.0.pop_front().unwrap();
                q.1 -= l as u64;
            }
            if q.1 as f64 + len as f64 > self.queue_bytes {
                st.drop_queue += 1;
                return None;
            }
            depart = self.advance(first, self.free_at.max(now), len);
            self.free_at = depart;
            q.0.push_back((depart, len));
            q.1 += len as u64;
            if q.1 > st.q_peak {
                st.q_peak = q.1;
            }
        }
        let sec = (now - first).as_secs() as usize;
        if st.per_sec_pkts.len() <= sec {
            st.per_sec_pkts.resize(sec + 1, 0);
        }
        st.per_sec_pkts[sec] += 1;

        let d = self.delay.as_secs_f64() + self.extra.as_secs_f64() + (r4 * 2.0 - 1.0) * self.jitter;
        Some(depart + Duration::from_secs_f64(d.max(0.0)))
    }
}

fn big_udp(addr: SocketAddr) -> Result<std::net::UdpSocket> {
    let s = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, Some(socket2::Protocol::UDP))?;
    let _ = s.set_recv_buffer_size(4 << 20);
    let _ = s.set_send_buffer_size(4 << 20);
    s.bind(&addr.into())?;
    Ok(s.into())
}

/// Wait until `t` on a dedicated thread. Timed sleeps on this machine overshoot by roughly a third
/// of their length (macOS timer coalescing: a 25 ms sleep came back a median 8 ms late), so sleep in
/// shrinking steps and spin for the last 2 ms.
fn wait_until(t: Instant) {
    loop {
        let now = Instant::now();
        if now >= t {
            return;
        }
        let rem = t - now;
        if rem > Duration::from_micros(700) {
            std::thread::sleep((rem - Duration::from_micros(500)).mul_f64(0.6));
        } else {
            std::hint::spin_loop();
        }
    }
}

/// Ask macOS for the tightest timer behaviour on the relay's timed threads.
fn tight_timers() {
    #[cfg(target_os = "macos")]
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

fn pct(v: &mut [u32], p: f64) -> u32 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[((v.len() - 1) as f64 * p).round() as usize]
}

pub async fn run(a: Args) -> Result<()> {
    let listen: SocketAddr = a.req("listen")?.parse()?;
    let upstream: SocketAddr = a.req("upstream")?.parse()?;
    let delay = Duration::from_secs_f64(a.f("delay-ms", 0.0) / 1000.0);
    let loss = a.f("loss-pct", 0.0) / 100.0;
    let rate = a.f("rate-bps", 0.0);
    let queue_bytes = a.f("queue-bytes", 0.0);
    let seed = a.u("seed", 1);
    let burst_loss = a.f("burst-loss-pct", 0.0) / 100.0;
    // mean run length 4: a cycle is 1/s trials (the last one starts the run) plus 3 more dropped,
    // so overall loss b = 4s/(1+3s)  =>  s = b/(4-3b)
    let burst_min = a.u("burst-min", 3) as u32;
    let burst_max = a.u("burst-max", 5) as u32;
    let mean_run = (burst_min + burst_max) as f64 / 2.0;
    // a cycle is 1/s trials (the last starts the run) plus mean_run-1 more dropped: b = L s / (1 + (L-1) s)
    let burst_start = if burst_loss > 0.0 { burst_loss / (mean_run - (mean_run - 1.0) * burst_loss) } else { 0.0 };
    let jitter = a.f("jitter-ms", 0.0) / 1000.0;
    let burst_gap = a.opt_u("burst-gap-ms").map(Duration::from_millis);
    let tail = a.opt("tail-drop").map(|v| {
        let p: Vec<u64> = v.split(',').map(|x| x.parse().unwrap()).collect();
        (p[0], p[1], p[2])
    });
    let out = a.req("out")?.to_string();
    let sched = a.opt("rate-sched").map(|s| s.to_string());
    let rev_extra = Duration::from_millis(a.u("rev-extra-ms", 0));
    let drop_next: Arc<Mutex<Option<(usize, Instant)>>> = Arc::new(Mutex::new(None));
    if let Some(cl) = a.opt("ctl-listen") {
        let sock = std::net::UdpSocket::bind(cl)?;
        let dn = drop_next.clone();
        std::thread::spawn(move || {
            tight_timers();
            let mut b = [0u8; 64];
            loop {
                let Ok(n) = sock.recv(&mut b) else { continue };
                if n >= 5 && b[0] == b'D' {
                    let min = u32::from_le_bytes(b[1..5].try_into().unwrap()) as usize;
                    *dn.lock().unwrap() = Some((min, Instant::now() + Duration::from_millis(100)));
                }
            }
        });
    }
    let qs = [Arc::new(Mutex::new((std::collections::VecDeque::new(), 0u64))), Arc::new(Mutex::new((std::collections::VecDeque::new(), 0u64)))];
    let blackout = Arc::new(Blackout {
        first: OnceLock::new(),
        first_file: a.opt("first-file").map(|s| s.to_string()),
        at: a.opt_u("blackout-at-ms").map(Duration::from_millis),
        len: Duration::from_millis(a.u("blackout-ms", 0)),
        trig_us: std::sync::atomic::AtomicU64::new(0),
    });
    if let Some(p) = a.opt("blackout-trigger").map(|s| s.to_string()) {
        let b = blackout.clone();
        std::thread::spawn(move || loop {
            if let Ok(s) = std::fs::read_to_string(&p) {
                if let Ok(v) = s.trim().parse::<u64>() {
                    b.trig_us.store(v, std::sync::atomic::Ordering::SeqCst);
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        });
    }

    let down = Arc::new(big_udp(listen)?);
    let up = Arc::new(big_udp("127.0.0.1:0".parse()?)?);
    up.connect(upstream)?;
    let client: Arc<Mutex<Option<SocketAddr>>> = Arc::new(Mutex::new(None));
    let stats = [Arc::new(Mutex::new(DirStats::default())), Arc::new(Mutex::new(DirStats::default()))];
    let mk = |i: usize| Shaper {
        delay,
        loss,
        burst_start,
        burst_left: 0,
        burst_min,
        burst_max,
        jitter,
        burst_gap,
        last_in: None,
        tail: if i == 1 { tail } else { None },
        rate,
        sched: sched.clone(),
        queue_bytes,
        q: qs[i].clone(),
        extra: if i == 0 { rev_extra } else { Duration::ZERO },
        drop_next: if i == 1 { Some(drop_next.clone()) } else { None },
        rng: seed.wrapping_mul(0x1000_0000_01B3).wrapping_add(i as u64 * 7919),
        free_at: Instant::now(),
        blackout: blackout.clone(),
        stats: stats[i].clone(),
    };

    // Four plain threads: one reader and one timed writer per direction.
    // direction 0: client -> upstream (receiver to sender)
    let (tx0, rx0) = mpsc::channel::<(Instant, Vec<u8>)>();
    {
        let (down, client, mut sh) = (down.clone(), client.clone(), mk(0));
        std::thread::spawn(move || {
            tight_timers();
            let mut buf = vec![0u8; 65536];
            loop {
                let Ok((n, from)) = down.recv_from(&mut buf) else { continue };
                *client.lock().unwrap() = Some(from);
                if let Some(t) = sh.ingress(Instant::now(), n) {
                    let _ = tx0.send((t, buf[..n].to_vec()));
                }
            }
        });
        let (up, st) = (up.clone(), stats[0].clone());
        std::thread::spawn(move || {
            tight_timers();
            while let Ok((t, pkt)) = rx0.recv() {
                wait_until(t);
                let ok = up.send(&pkt).is_ok();
                let over = Instant::now().saturating_duration_since(t).as_micros() as u32;
                let mut s = st.lock().unwrap();
                if ok {
                    s.pkts_out += 1;
                    s.bytes_out += pkt.len() as u64;
                } else {
                    s.send_errors += 1;
                }
                s.overshoot_us.push(over);
            }
        });
    }
    // direction 1: upstream -> client (sender to receiver)
    let (tx1, rx1) = mpsc::channel::<(Instant, Vec<u8>)>();
    {
        let sh = Arc::new(Mutex::new(mk(1)));
        {
            let (up, sh, tx1) = (up.clone(), sh.clone(), tx1.clone());
            std::thread::spawn(move || {
                tight_timers();
                let mut buf = vec![0u8; 65536];
                loop {
                    let Ok(n) = up.recv(&mut buf) else { continue };
                    let r = sh.lock().unwrap().ingress(Instant::now(), n);
                    if let Some(t) = r {
                        let _ = tx1.send((t, buf[..n].to_vec()));
                    }
                }
            });
        }
        // deep-X: an unresponsive constant-rate bulk flow from another sender, sharing this direction's FIFO
        // ("start_ms,end_ms,bytes_per_s" from the first packet; 1,200-byte packets, discarded at egress)
        if let Some(x) = a.opt("xflood") {
            let v: Vec<f64> = x.split(',').map(|y| y.parse().unwrap()).collect();
            let (x0, x1, xr) = (v[0], v[1], v[2]);
            let (sh, tx1, blackout, st) = (sh.clone(), tx1.clone(), blackout.clone(), stats[1].clone());
            std::thread::spawn(move || {
                tight_timers();
                let first = loop {
                    if let Some((f, _)) = blackout.first.get() {
                        break *f;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                };
                let gap = Duration::from_secs_f64(1200.0 / xr);
                let mut t = first + Duration::from_secs_f64(x0 / 1000.0);
                let end = first + Duration::from_secs_f64(x1 / 1000.0);
                while t < end {
                    wait_until(t);
                    let r = sh.lock().unwrap().ingress(Instant::now(), 1200);
                    let mut s = st.lock().unwrap();
                    s.x_pkts += 1;
                    match r {
                        Some(d) => {
                            drop(s);
                            let _ = tx1.send((d, Vec::new()));
                        }
                        None => s.x_dropped += 1,
                    }
                    t += gap;
                }
            });
        }
        let (down, client, st) = (down.clone(), client.clone(), stats[1].clone());
        std::thread::spawn(move || {
            tight_timers();
            while let Ok((t, pkt)) = rx1.recv() {
                wait_until(t);
                if pkt.is_empty() {
                    continue;
                }
                let to = *client.lock().unwrap();
                let ok = match to {
                    Some(to) => down.send_to(&pkt, to).is_ok(),
                    None => false,
                };
                let over = Instant::now().saturating_duration_since(t).as_micros() as u32;
                let mut s = st.lock().unwrap();
                if ok {
                    s.pkts_out += 1;
                    s.bytes_out += pkt.len() as u64;
                } else {
                    s.send_errors += 1;
                }
                s.overshoot_us.push(over);
            }
        });
    }

    // queue depth sampler: every 10 ms from the first packet, both directions
    {
        let (qs, stats, blackout) = (qs.clone(), stats.clone(), blackout.clone());
        std::thread::spawn(move || {
            tight_timers();
            let first = loop {
                if let Some((f, _)) = blackout.first.get() {
                    break *f;
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            let mut k = 1u32;
            loop {
                let t = first + Duration::from_millis(10 * k as u64);
                wait_until(t);
                for i in 0..2 {
                    let now = Instant::now();
                    let v = {
                        let mut q = qs[i].lock().unwrap();
                        while q.0.front().map(|x| x.0 <= now).unwrap_or(false) {
                            let (_, l) = q.0.pop_front().unwrap();
                            q.1 -= l as u64;
                        }
                        q.1
                    };
                    stats[i].lock().unwrap().q10.push(v);
                }
                k += 1;
            }
        });
    }

    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }

    let mut dirs = Vec::new();
    for (i, name) in ["recv_to_send", "send_to_recv"].iter().enumerate() {
        let mut s = stats[i].lock().unwrap();
        let (p50, p99, mx) = (pct(&mut s.overshoot_us, 0.5), pct(&mut s.overshoot_us, 0.99), pct(&mut s.overshoot_us, 1.0));
        dirs.push(format!(
            "\"{name}\":{{\"pkts_in\":{},\"bytes_in\":{},\"drop_loss\":{},\"drop_queue\":{},\"drop_blackout\":{},\"drop_tail\":{},\"burst_runs\":{},\"burst_cut\":{},\"pkts_out\":{},\"bytes_out\":{},\"send_errors\":{},\"drop_ctl\":{},\"x_pkts\":{},\"x_dropped\":{},\"ctl_drops\":{:?},\"q_peak\":{},\"q10\":{:?},\"overshoot_us_p50\":{p50},\"overshoot_us_p99\":{p99},\"overshoot_us_max\":{mx},\"per_sec_pkts\":{:?},\"per_sec_bytes_in\":{:?}}}",
            s.pkts_in, s.bytes_in, s.drop_loss, s.drop_queue, s.drop_blackout, s.drop_tail, s.burst_runs, s.burst_cut, s.pkts_out, s.bytes_out, s.send_errors, s.drop_ctl, s.x_pkts, s.x_dropped, s.ctl_drops.iter().map(|x| [x.0, x.1 as u64]).collect::<Vec<_>>(), s.q_peak, s.q10, s.per_sec_pkts, s.per_sec_bytes
        ));
    }
    let tr = blackout.trig_us.load(std::sync::atomic::Ordering::SeqCst);
    let (first_us, b_start, b_end) = match blackout.first.get() {
        Some((_, us)) if tr > 0 => (*us, tr, tr + blackout.len.as_micros() as u64),
        Some((_, us)) => {
            let s = blackout.at.map(|at| us + at.as_micros() as u64).unwrap_or(0);
            (*us, s, if s > 0 { s + blackout.len.as_micros() as u64 } else { 0 })
        }
        None => (0, 0, 0),
    };
    std::fs::write(
        &out,
        format!(
            "{{\"first_pkt_us\":{first_us},\"blackout_start_us\":{b_start},\"blackout_end_us\":{b_end},\"delay_ms\":{},\"loss_pct\":{},\"rate_bps\":{rate},\"rate_sched\":{},\"rev_extra_ms\":{},\"queue_bytes\":{queue_bytes},\"seed\":{seed},{}}}\n",
            delay.as_secs_f64() * 1000.0, loss * 100.0, jstr(sched.as_deref().unwrap_or("-")), rev_extra.as_millis(), dirs.join(",")
        ),
    )?;
    Ok(())
}
