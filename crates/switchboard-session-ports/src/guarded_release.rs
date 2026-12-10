//! A prepared reply and the release barrier it passes at hand-over (`mac-cutover/DEL-15`).
//!
//! A server that sends a read reply over a network holds it as a [`GuardedReply`]: the reply,
//! and either no fence (a refusal or a machine-wide ending says nothing about a session) or the
//! barrier the reply was admitted under together with the refusal to send instead. The server
//! encodes the reply first, then asks the barrier to run its hand-over. The barrier runs the
//! hand-over only while the authority still holds, under the same lock every revocation takes,
//! so no revocation can fall between the check and the hand-over.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// The authority a reply was admitted under was revoked before it was handed over.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReleaseRevoked;

/// The barrier one admitted read's replies pass at hand-over.
pub trait ReleaseBarrier: Send + Sync {
    /// Runs `deliver` while the authority the read was admitted under still holds, under the
    /// barrier's lock. `deliver` must not wait: every revocation waits for it.
    ///
    /// # Errors
    ///
    /// [`ReleaseRevoked`] when any value the read was admitted under has advanced; `deliver`
    /// then never runs.
    fn hand_over<'call>(
        &'call self,
        deliver: Box<dyn FnOnce() + Send + 'call>,
    ) -> Pin<Box<dyn Future<Output = Result<(), ReleaseRevoked>> + Send + 'call>>;
}

/// How a prepared reply may be handed over.
pub enum ReleaseGuard<Reply> {
    /// The reply says nothing about any session; it is handed over as it is.
    Unfenced,
    /// The reply is handed over only through `barrier`; when the barrier refuses, `refusal` is
    /// handed over instead, and a follow ends with it.
    Fenced {
        barrier: Arc<dyn ReleaseBarrier>,
        refusal: Reply,
    },
}

/// A read reply prepared for hand-over, with the guard it must pass.
pub struct GuardedReply<Reply> {
    reply: Reply,
    guard: ReleaseGuard<Reply>,
}

impl<Reply> GuardedReply<Reply> {
    /// A reply that says nothing about any session.
    #[must_use]
    pub fn unfenced(reply: Reply) -> Self {
        Self {
            reply,
            guard: ReleaseGuard::Unfenced,
        }
    }

    /// A reply handed over only through `barrier`, with `refusal` sent in its place when the
    /// barrier refuses.
    #[must_use]
    pub fn fenced(reply: Reply, barrier: Arc<dyn ReleaseBarrier>, refusal: Reply) -> Self {
        Self {
            reply,
            guard: ReleaseGuard::Fenced { barrier, refusal },
        }
    }

    #[must_use]
    pub fn reply(&self) -> &Reply {
        &self.reply
    }

    #[must_use]
    pub fn into_parts(self) -> (Reply, ReleaseGuard<Reply>) {
        (self.reply, self.guard)
    }
}
