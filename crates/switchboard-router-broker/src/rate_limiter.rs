//! Shared token buckets for socket admission and credential minting.
use router_clock::{ClockInstant, RuntimeClock};
use std::{sync::Arc, time::Duration};

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) connections: usize,
    burst: u64,
    refill_interval: Duration,
    deadline: Duration,
}

impl Limits {
    pub(crate) const MINT_ACCEPT: Self = Self {
        connections: 8,
        burst: 8,
        refill_interval: Duration::from_millis(500),
        // Long enough for a refresh and a mint, and below the gateway's own 20 s wait.
        deadline: Duration::from_secs(15),
    };

    pub(crate) const MINT_PER_TARGET: Self = Self {
        burst: 3,
        refill_interval: Duration::from_secs(5),
        ..Self::MINT_ACCEPT
    };
    pub(crate) const MINT_AGGREGATE: Self = Self {
        burst: 6,
        refill_interval: Duration::from_secs(2),
        ..Self::MINT_ACCEPT
    };

    pub(crate) const BROKER: Self = Self {
        connections: 16,
        burst: 16,
        refill_interval: Duration::from_millis(250),
        deadline: Duration::from_secs(5),
    };

    /// The socket of the terminal client's daemon. A picture of 4 MB comes in 256 pieces, one
    /// connection each. Only this user can open the socket, and every connection is authenticated.
    pub(crate) const DAEMON: Self = Self {
        connections: 32,
        burst: 32,
        refill_interval: Duration::from_millis(5),
        deadline: Duration::from_secs(5),
    };
}

pub(crate) struct AcceptRateLimiter {
    clock: Arc<dyn RuntimeClock>,
    limits: Limits,
    refilled_at: ClockInstant,
    last_debit: ClockInstant,
    credit_ns: u128,
}

impl AcceptRateLimiter {
    pub(crate) fn new(clock: Arc<dyn RuntimeClock>, limits: Limits) -> Self {
        let now = clock.monotonic_now();
        Self {
            refilled_at: now,
            last_debit: now,
            clock,
            limits,
            credit_ns: u128::from(limits.burst) * limits.refill_interval.as_nanos(),
        }
    }

    pub(crate) fn opening_deadline(&self) -> ClockInstant {
        self.last_debit.after(self.limits.deadline)
    }

    pub(crate) fn daemon_bucket(clock: Arc<dyn RuntimeClock>) -> Self {
        Self::new(clock, Limits::DAEMON)
    }

    pub(crate) fn last_activity(&self) -> ClockInstant {
        self.last_debit
    }

    // Refill without spending so one refusal cannot drain a different bucket.
    pub(crate) fn can_admit(&mut self) -> Result<(), u64> {
        let now = self.clock.monotonic_now();
        let elapsed = now.saturating_duration_since(self.refilled_at).as_nanos();
        self.refilled_at = now;
        let cost = self.limits.refill_interval.as_nanos();
        self.credit_ns = (self.credit_ns + elapsed).min(u128::from(self.limits.burst) * cost);
        if self.credit_ns < cost {
            return Err(
                u64::try_from((cost - self.credit_ns).div_ceil(1_000_000)).unwrap_or(u64::MAX)
            );
        }
        Ok(())
    }

    pub(crate) fn commit_debit(&mut self) {
        self.credit_ns -= self.limits.refill_interval.as_nanos();
        self.last_debit = self.refilled_at;
    }

    pub(crate) fn admit(&mut self) -> bool {
        if self.can_admit().is_err() {
            return false;
        }
        self.commit_debit();
        true
    }
}
