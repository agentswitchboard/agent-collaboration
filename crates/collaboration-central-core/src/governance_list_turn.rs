//! Whether a governance list's caller holds the organization turn, and the
//! turn its lazy expiry (`data-and-access-spec` DA-R3) commits in. The runtime
//! methods that choose the turn live in `workspace_governance::lazy_expiry`;
//! these types depend on nothing in the runtime, so the runtime may name them.
use fleet_runtime::TurnGuard;

/// Whether the caller of a governance list already holds the organization turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ListTurn {
    /// The caller holds the organization turn for the whole call.
    Held,
    /// The caller holds no turn; an expiry takes it only when a row is due.
    NotHeld,
}

/// How a list commits the endings of its due rows.
pub(crate) enum ExpiryPass<'turn> {
    /// Nothing was due and the caller holds no turn: nothing to expire.
    NothingDue,
    /// Read the pending rows again and commit their endings; the guard, when
    /// present, is the turn this list took for them.
    Expire(Option<TurnGuard<'turn>>),
}

/// A one-way flag one task raises and one other task awaits.
#[cfg(feature = "test-support")]
#[derive(Default)]
struct HoldSignal {
    raised: std::sync::atomic::AtomicBool,
    waiter: futures_util::task::AtomicWaker,
}

#[cfg(feature = "test-support")]
impl HoldSignal {
    fn raise(&self) {
        self.raised.store(true, std::sync::atomic::Ordering::SeqCst);
        self.waiter.wake();
    }

    async fn raised(&self) {
        std::future::poll_fn(|context| {
            self.waiter.register(context.waker());
            if self.raised.load(std::sync::atomic::Ordering::SeqCst) {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .await;
    }
}

/// The runtime's side of one armed expiry hold.
#[cfg(feature = "test-support")]
pub(crate) struct ArmedExpiryHold {
    arrived: std::sync::Arc<HoldSignal>,
    released: std::sync::Arc<HoldSignal>,
}

#[cfg(feature = "test-support")]
impl ArmedExpiryHold {
    /// Arm one hold: the runtime keeps the first half, the test the second.
    pub(crate) fn arm() -> (Self, GovernanceExpiryHold) {
        let armed = Self {
            arrived: std::sync::Arc::default(),
            released: std::sync::Arc::default(),
        };
        let hold = GovernanceExpiryHold {
            arrived: armed.arrived.clone(),
            released: armed.released.clone(),
        };
        (armed, hold)
    }

    /// Tell the test a planned expiry reached its commit, then wait for its
    /// release.
    pub(crate) async fn wait_for_release(self) {
        self.arrived.raise();
        self.released.raised().await;
    }
}

/// A test's handle on one armed expiry hold. Dropping it releases the expiry.
#[cfg(feature = "test-support")]
pub struct GovernanceExpiryHold {
    arrived: std::sync::Arc<HoldSignal>,
    released: std::sync::Arc<HoldSignal>,
}

#[cfg(feature = "test-support")]
impl GovernanceExpiryHold {
    /// Resolves once a planned expiry waits at its commit.
    pub async fn until_held(&mut self) {
        self.arrived.raised().await;
    }

    /// Lets the held expiry commit.
    pub fn release(self) {
        drop(self);
    }
}

#[cfg(feature = "test-support")]
impl Drop for GovernanceExpiryHold {
    fn drop(&mut self) {
        self.released.raise();
    }
}
