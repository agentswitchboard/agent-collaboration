//! Tells the log why an accepted connection ended, once for each change of the reason.

use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

/// How an open connection to Central ended. It never holds text from a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ConnectionEnd {
    /// Central closed it, with this code when it sent one.
    ClosedByCentral(Option<CloseCode>),
    /// The connection broke off without a close from Central.
    TransportLost,
    /// Central left our heartbeats, or a batch of receipts, without an answer.
    NoAnswer,
    /// A frame could not be accepted, or the answer to it could not be written.
    ExchangeFailed,
}

/// The reason that the log named last. A Central that refuses each new connection for the
/// same reason gives one line, not one for each connection.
#[derive(Default)]
pub(super) struct ConnectionEnds {
    told: Option<ConnectionEnd>,
}

impl ConnectionEnds {
    /// The connection works, so its end is news again.
    pub(super) fn heartbeat_answered(&mut self) {
        self.told = None;
    }

    pub(super) fn ended(&mut self, end: ConnectionEnd) {
        if self.told.replace(end) == Some(end) {
            return;
        }
        match end {
            ConnectionEnd::ClosedByCentral(Some(code)) => log::warn!(
                "Central closed the link with code {} ({code:?})",
                u16::from(code)
            ),
            ConnectionEnd::ClosedByCentral(None) => {
                log::warn!("Central closed the link without a code");
            }
            ConnectionEnd::TransportLost => {
                log::warn!("the link to Central broke off");
            }
            ConnectionEnd::NoAnswer => {
                log::warn!("Central stopped answering on the link");
            }
            ConnectionEnd::ExchangeFailed => {
                log::warn!("the link to Central ended because a frame could not be handled")
            }
        }
    }
}
