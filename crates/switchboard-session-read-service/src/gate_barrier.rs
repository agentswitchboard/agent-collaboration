//! One admitted read's release barrier for a server's own hand-over: the revocation gate and
//! the exact fence the read was admitted under (the queried workspaces only).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use switchboard_session_ports::{ReleaseBarrier, ReleaseRevoked};

use crate::revocation_gate::{ReleaseFence, RevocationGate};

pub(crate) struct GateBarrier {
    gate: Arc<RevocationGate>,
    fence: ReleaseFence,
}

impl GateBarrier {
    pub(crate) fn new(gate: Arc<RevocationGate>, fence: ReleaseFence) -> Self {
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
