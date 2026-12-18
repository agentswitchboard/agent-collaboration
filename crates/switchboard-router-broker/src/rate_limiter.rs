//! Shared token buckets for socket admission and credential minting.
use router_clock::{ClockInstant, RuntimeClock};
use std::{sync::Arc, time::Duration};

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) connections: usize,
    burst: u64,
    rate: u64,
    deadline: Duration,
}

impl Limits {
    pub(crate) const MINT: Self = Self {
        connections: 8,
        burst: 10,
        rate: 2,
        deadline: Duration::from_secs(2),
    };

    pub(crate) const BROKER: Self = Self {
        connections: 16,
        burst: 16,
        rate: 4,
        deadline: Duration::from_secs(5),
    };
}

pub(crate) struct AcceptRateLimiter {
    clock: Arc<dyn RuntimeClock>,
    limits: Limits,
    last: ClockInstant,
    credit: u128,
}

const UNIT: u128 = 1_000_000_000;

impl AcceptRateLimiter {
    pub(crate) fn new(clock: Arc<dyn RuntimeClock>, limits: Limits) -> Self {
        Self {
            last: clock.monotonic_now(),
            clock,
            limits,
            credit: u128::from(limits.burst) * UNIT,
        }
    }

    pub(crate) fn opening_deadline(&self) -> ClockInstant {
        self.last.after(self.limits.deadline)
    }

    pub(crate) fn daemon_bucket(clock: Arc<dyn RuntimeClock>) -> Self {
        Self::new(
            clock,
            Limits {
                connections: 32,
                burst: 32,
                rate: 8,
                deadline: Duration::from_secs(5),
            },
        )
    }

    pub(crate) fn mint_bucket(clock: Arc<dyn RuntimeClock>) -> Self {
        Self::new(clock, Limits::MINT)
    }

    pub(crate) fn retry_after_ms(&self) -> u64 {
        let ns = UNIT
            .saturating_sub(self.credit)
            .div_ceil(u128::from(self.limits.rate));
        u64::try_from(ns.div_ceil(1_000_000))
            .unwrap_or(300_000)
            .clamp(1, 300_000)
    }

    pub(crate) fn admit(&mut self) -> bool {
        let now = self.clock.monotonic_now();
        let elapsed = now.saturating_duration_since(self.last).as_nanos();
        self.last = now;
        self.credit = (self.credit + elapsed * u128::from(self.limits.rate))
            .min(u128::from(self.limits.burst) * UNIT);
        if self.credit < UNIT {
            return false;
        }
        self.credit -= UNIT;
        true
    }
}
