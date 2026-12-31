//! Determine whether an SDK error arrived from a connection known to be ending.

use agent_client_protocol::Error;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub(crate) struct WriterReplySignals {
    pub(super) shutdown: CancellationToken,
    transport_ending: CancellationToken,
}

impl WriterReplySignals {
    pub(crate) const fn new(
        shutdown: CancellationToken,
        transport_ending: CancellationToken,
    ) -> Self {
        Self {
            shutdown,
            transport_ending,
        }
    }

    pub(super) fn stopping(&self) -> bool {
        self.shutdown.is_cancelled() || self.transport_ending.is_cancelled()
    }

    pub(super) fn transport_ended(&self, incoming_closed: bool, error: &Error) -> bool {
        self.transport_ending.is_cancelled()
            || incoming_closed
            || agent_client_protocol::is_incoming_transport_closed(error)
    }

    pub(crate) fn reply_lost(&self, incoming_closed: bool, error: &Error) -> bool {
        error_reply_lost(&self.shutdown, error, |error| {
            self.transport_ended(incoming_closed, error)
        })
    }
}

pub(super) fn error_reply_lost(
    shutdown: &CancellationToken,
    error: &Error,
    transport_ended: impl FnOnce(&Error) -> bool,
) -> bool {
    shutdown.is_cancelled() || transport_ended(error)
}
