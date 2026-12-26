//! The Router's in-process read service (M20). The composition root makes one; each reader
//! connection takes its own [`ReadConnection`].

use std::sync::Arc;

use crate::read_connection::ReadConnection;
use crate::read_core::{ReadCore, ReadServiceParts};

/// The read service. A clone is the same service: its connections share one pin table.
#[derive(Clone)]
pub struct SessionReadService {
    core: Arc<ReadCore>,
}

impl SessionReadService {
    #[must_use]
    pub fn new(parts: ReadServiceParts) -> Self {
        Self {
            core: Arc::new(ReadCore::new(parts)),
        }
    }

    #[must_use]
    pub fn with_waiting_reasons(
        parts: ReadServiceParts,
        waits: Option<Arc<dyn crate::WaitingReasonPort>>,
    ) -> Self {
        let mut core = ReadCore::new(parts);
        core.waits = waits;
        Self {
            core: Arc::new(core),
        }
    }

    /// A new reader connection; its pins go when it drops.
    #[must_use]
    pub fn connect(&self) -> ReadConnection {
        let id = self.core.next_connection_id();
        ReadConnection::new(Arc::clone(&self.core), id)
    }
}
