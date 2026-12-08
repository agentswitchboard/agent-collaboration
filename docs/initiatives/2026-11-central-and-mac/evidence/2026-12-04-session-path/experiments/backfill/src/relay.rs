//! Userland UDP relay between receiver (client side) and sender (upstream).
//! Per direction, in this order: blackout drop, seeded random loss, rate cap with a bounded
//! tail-drop queue (strict serialisation at `rate` bytes/s of UDP payload), fixed one-way delay.
use std::{
    net::SocketAddr,
    sync::{mpsc, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use anyhow::Result;

use crate::common::{now_us, Args};

#[derive(Default)]
struct DirStats {
    pkts_in: u64,
    bytes_in: u64,
    drop_loss: u64,
    drop_queue: u64,
    drop_blackout: u64,
    pkts_out: u64,
    bytes_out: u64,
    send_errors: u64,
    overshoot_us: Vec<u32>,
    bursts: u64,
    per_sec_pkts: Vec<u32>,
}

struct Blackout {
    first: OnceLock<(Instant, u64)>,
    at: Option<Duration>,
    len: Duration,
}

impl Blackout {
    fn active(&self, now: Instant) -> bool {
        let (first, _) = *self.first.get_or_init(|| (now, now_us()));
        match self.at {
            Some(at) => now >= first + at && now < first + at + self.len,
            None => false,
        }
    }
}

struct Shaper {
    delay: Duration,
    loss: f64,
    rate: f64,
    queue_bytes: f64,
    rng: u64,
    free_at: Instant,
    /// half-width of uniform per-packet jitter on the one-way delay; FIFO order is kept
    jitter: Duration,
    last_release: Instant,
    /// bursty loss: chance per packet (outside a burst) that a burst starts; burst length uniform in [burst_min, burst_max]
    burst_start_p: f64,
    burst_min: u64,
    burst_max: u64,
    burst_left: u64,
    blackout: Arc<Blackout>,
    stats: Arc<Mutex<DirStats>>,
}

impl Shaper {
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
        let mut st = self.stats.lock().unwrap();
        st.pkts_in += 1;
        st.bytes_in += len as u64;
        if blackout {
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
        if self.burst_start_p > 0.0 {
            drop(st);
            let r = self.rand01();
            if r < self.burst_start_p {
                let span = self.burst_max - self.burst_min + 1;
                let len = self.burst_min + ((self.rand01() * span as f64) as u64).min(span - 1);
                self.burst_left = len - 1;
                let mut st = self.stats.lock().unwrap();
                st.drop_loss += 1;
                st.bursts += 1;
                return None;
            }
            st = self.stats.lock().unwrap();
        }
        let mut depart = now;
        if self.rate > 0.0 {
            let backlog = if self.free_at > now { (self.free_at - now).as_secs_f64() * self.rate } else { 0.0 };
            if backlog + len as f64 > self.queue_bytes {
                st.drop_queue += 1;
                return None;
            }
            depart = self.free_at.max(now) + Duration::from_secs_f64(len as f64 / self.rate);
            self.free_at = depart;
        }
        let sec = (now - first).as_secs() as usize;
        if st.per_sec_pkts.len() <= sec {
            st.per_sec_pkts.resize(sec + 1, 0);
        }
        st.per_sec_pkts[sec] += 1;
        drop(st);
        let mut release = depart + self.delay;
        if !self.jitter.is_zero() {
            let j = (self.rand01() * 2.0 - 1.0) * self.jitter.as_secs_f64();
            release = if j >= 0.0 { release + Duration::from_secs_f64(j) } else { release - Duration::from_secs_f64(-j) };
            release = release.max(self.last_release);
            self.last_release = release;
        }
        Some(release)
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
        if rem > Duration::from_millis(2) {
            std::thread::sleep((rem - Duration::from_micros(1500)).mul_f64(0.6));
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
    let out = a.req("out")?.to_string();
    let blackout = Arc::new(Blackout {
        first: OnceLock::new(),
        at: a.opt_u("blackout-at-ms").map(Duration::from_millis),
        len: Duration::from_millis(a.u("blackout-ms", 0)),
    });

    let down = Arc::new(big_udp(listen)?);
    let up = Arc::new(big_udp("127.0.0.1:0".parse()?)?);
    up.connect(upstream)?;
    let client: Arc<Mutex<Option<SocketAddr>>> = Arc::new(Mutex::new(None));
    let stats = [Arc::new(Mutex::new(DirStats::default())), Arc::new(Mutex::new(DirStats::default()))];
    let mk = |i: usize| Shaper {
        delay,
        loss,
        rate,
        queue_bytes,
        rng: seed.wrapping_mul(0x1000_0000_01B3).wrapping_add(i as u64 * 7919),
        free_at: Instant::now(),
        jitter: Duration::from_secs_f64(a.f("jitter-ms", 0.0) / 1000.0),
        last_release: Instant::now(),
        burst_start_p: a.f("burst-start-p", 0.0),
        burst_min: a.u("burst-min", 3),
        burst_max: a.u("burst-max", 8),
        burst_left: 0,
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
        let (up, mut sh) = (up.clone(), mk(1));
        std::thread::spawn(move || {
            tight_timers();
            let mut buf = vec![0u8; 65536];
            loop {
                let Ok(n) = up.recv(&mut buf) else { continue };
                if let Some(t) = sh.ingress(Instant::now(), n) {
                    let _ = tx1.send((t, buf[..n].to_vec()));
                }
            }
        });
        let (down, client, st) = (down.clone(), client.clone(), stats[1].clone());
        std::thread::spawn(move || {
            tight_timers();
            while let Ok((t, pkt)) = rx1.recv() {
                wait_until(t);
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

    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }

    let mut dirs = Vec::new();
    for (i, name) in ["recv_to_send", "send_to_recv"].iter().enumerate() {
        let mut s = stats[i].lock().unwrap();
        let (p50, p99, mx) = (pct(&mut s.overshoot_us, 0.5), pct(&mut s.overshoot_us, 0.99), pct(&mut s.overshoot_us, 1.0));
        dirs.push(format!(
            "\"{name}\":{{\"pkts_in\":{},\"bytes_in\":{},\"drop_loss\":{},\"bursts\":{},\"drop_queue\":{},\"drop_blackout\":{},\"pkts_out\":{},\"bytes_out\":{},\"send_errors\":{},\"overshoot_us_p50\":{p50},\"overshoot_us_p99\":{p99},\"overshoot_us_max\":{mx},\"per_sec_pkts\":{:?}}}",
            s.pkts_in, s.bytes_in, s.drop_loss, s.bursts, s.drop_queue, s.drop_blackout, s.pkts_out, s.bytes_out, s.send_errors, s.per_sec_pkts
        ));
    }
    let (first_us, b_start, b_end) = match blackout.first.get() {
        Some((_, us)) => {
            let s = blackout.at.map(|at| us + at.as_micros() as u64).unwrap_or(0);
            (*us, s, if s > 0 { s + blackout.len.as_micros() as u64 } else { 0 })
        }
        None => (0, 0, 0),
    };
    std::fs::write(
        &out,
        format!(
            "{{\"first_pkt_us\":{first_us},\"blackout_start_us\":{b_start},\"blackout_end_us\":{b_end},\"delay_ms\":{},\"loss_pct\":{},\"rate_bps\":{rate},\"queue_bytes\":{queue_bytes},\"seed\":{seed},{}}}\n",
            delay.as_secs_f64() * 1000.0, loss * 100.0, dirs.join(",")
        ),
    )?;
    Ok(())
}
