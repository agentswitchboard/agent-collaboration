//! When the Mac wrote each packet, by the injected clock.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};

use router_clock::{ClockInstant, ManualClock, RuntimeClock};

/// The clock's two readings at one write.
#[derive(Clone, Copy, Debug)]
pub(super) struct WrittenAt {
    pub(super) monotonic: ClockInstant,
    pub(super) utc_ms: i64,
}

impl WrittenAt {
    pub(super) fn now(clock: &ManualClock) -> Self {
        Self {
            monotonic: clock.monotonic_now(),
            utc_ms: clock.utc_now().timestamp_millis(),
        }
    }
}

type PortWrites = VecDeque<(Vec<u8>, WrittenAt)>;

/// The simulated network shows a packet only after the step that wrote it, and
/// a case may move the clock in that same step. The Mac's socket therefore
/// records the time of each write here, and the packet takes it from here.
#[derive(Clone, Default)]
pub(super) struct WriteTimes {
    unclaimed: Arc<Mutex<BTreeMap<u16, PortWrites>>>,
}

impl WriteTimes {
    pub(super) fn record(&self, port: u16, bytes: &[u8], at: WrittenAt) {
        self.unclaimed
            .lock()
            .unwrap()
            .entry(port)
            .or_default()
            .push_back((bytes.to_vec(), at));
    }

    /// The time of the write that made this packet. One write is one packet;
    /// earlier writes that a fault dropped never show up and are passed over.
    pub(super) fn claim(&self, port: u16, packet: &[u8]) -> Option<WrittenAt> {
        let mut unclaimed = self.unclaimed.lock().unwrap();
        let writes = unclaimed.get_mut(&port)?;
        let index = writes.iter().position(|(bytes, _)| bytes == packet)?;
        writes.drain(..=index).next_back().map(|(_, at)| at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_packet_keeps_the_time_of_its_write_when_the_clock_moves_before_it_is_seen() {
        let clock = ManualClock::new("2026-11-15T09:00:00Z".parse().unwrap());
        let times = WriteTimes::default();
        let written = clock.monotonic_now();
        times.record(1, b"dropped by a partition", WrittenAt::now(&clock));
        times.record(1, b"batch", WrittenAt::now(&clock));
        clock.advance(Duration::from_secs(5)).unwrap();
        times.record(1, b"later", WrittenAt::now(&clock));

        assert_eq!(times.claim(1, b"batch").unwrap().monotonic, written);
        assert_eq!(
            times.claim(1, b"later").unwrap().monotonic,
            written.after(Duration::from_secs(5))
        );
        assert!(times.claim(1, b"batch").is_none());
        assert!(times.claim(2, b"later").is_none());
    }
}
