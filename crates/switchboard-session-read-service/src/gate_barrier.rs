//! One admitted read's release barrier for a server's own hand-over: the revocation gate and
//! the exact fence the read was admitted under (the queried workspaces only). The command owner
//! guards its body range reads with the same barrier (`mac-cutover/DEL-16`).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use switchboard_session_ports::{ReleaseBarrier, ReleaseRevoked};

use crate::revocation_gate::{ReleaseFence, RevocationGate};

/// Hands a prepared reply over only while `fence` still holds at `gate`.
pub struct GateBarrier {
    gate: Arc<RevocationGate>,
    fence: ReleaseFence,
}

impl GateBarrier {
    #[must_use]
    pub fn new(gate: Arc<RevocationGate>, fence: ReleaseFence) -> Self {
        Self { gate, fence }
    }
}

impl ReleaseBarrier for GateBarrier {
    fn hand_over<'call>(
        &'call self,
        deliver: Box<dyn FnOnce() + Send + 'call>,
    ) -> Pin<Box<dyn Future<Output = Result<(), ReleaseRevoked>> + Send + 'call>> {
        Box::pin(async move {
            self.gate
                .hand_over(&self.fence, deliver)
                .await
                .map_err(|_| ReleaseRevoked)
        })
    }
}
